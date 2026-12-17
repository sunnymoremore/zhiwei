// Unread message notifications (1.6.6): subscribes to SSE and, on "unread present", does three things —
// 1) flashes the browser tab title (noticeable even when switched away); 2) a desktop Notification (needs permission); 3) a short alert sound.
// Subscribes only when the backend toggle is on; users can mute a specific app individually (localStorage).
import { useEffect, useRef, useState } from 'react';
import { api } from './client';

export interface UnreadNotifyState {
  enabled: boolean; // backend master toggle
  byEnv: boolean; // whether the toggle comes from the .env default (never explicitly set)
  pollSec: number; // current polling interval
  muted: boolean; // whether this app is muted
  hasUnread: boolean; // whether there are unread messages now
  supported: boolean; // whether the browser supports desktop notifications
  grant: () => Promise<void>; // request desktop notification permission
  toggleMute: () => void;
  check: () => Promise<void>; // check once manually
  setEnabled: (on: boolean) => Promise<void>; // system admins toggle the master switch (takes effect immediately)
  setPollSec: (sec: number) => Promise<void>; // system admins adjust the polling interval
  refresh: () => void; // re-read toggles / re-subscribe
  testAlert: () => void; // trigger an alert manually (validates all three surfaces)
  dismiss: () => void; // dismiss the current alert manually (it also auto-dismisses once the red dot clears)
}

const muteKey = (id: string | undefined) => `zhiwei_unread_muted_${id || ''}`;
const baseTitle = typeof document !== 'undefined' ? document.title : '';

export function useUnreadNotify(id: string | undefined, instName: string): UnreadNotifyState {
  const [enabled, setEnabled] = useState(false);
  const [byEnv, setByEnv] = useState(true);
  const [pollSec, setPollSecState] = useState(30);
  const [version, setVersion] = useState(0); // increment to re-read config / re-subscribe
  const [muted, setMuted] = useState(() => {
    try {
      return window.localStorage.getItem(muteKey(id)) === '1';
    } catch {
      return false;
    }
  });
  const [hasUnread, setHasUnread] = useState(false);
  const [supported] = useState(() => typeof window !== 'undefined' && 'Notification' in window);
  const [perm, setPerm] = useState<NotificationPermission | 'unsupported'>(
    typeof window !== 'undefined' && 'Notification' in window ? Notification.permission : 'unsupported',
  );
  const blinkRef = useRef<number | null>(null);
  const audioCtxRef = useRef<AudioContext | null>(null);
  const dismissedRef = useRef(false); // the user has seen / manually dismissed the current alert; auto-resets once the red dot clears
  const notifRef = useRef<Notification | null>(null);

  // Alert sound: two short "dings" synthesized with Web Audio, no audio file needed.
  const beep = () => {
    try {
      const Ctx = window.AudioContext || (window as any).webkitAudioContext;
      if (!Ctx) return;
      const ctx = audioCtxRef.current || (audioCtxRef.current = new Ctx());
      // Browser autoplay policy: unlock after the user's first interaction on the page, otherwise ctx stays suspended when the SSE arrives and no sound plays.
      if (ctx.state === 'suspended') void ctx.resume();
      [0, 0.18].forEach((delay) => {
        const o = ctx.createOscillator();
        const g = ctx.createGain();
        o.type = 'sine';
        o.frequency.value = 880;
        g.gain.setValueAtTime(0.0001, ctx.currentTime + delay);
        g.gain.exponentialRampToValueAtTime(0.12, ctx.currentTime + delay + 0.02);
        g.gain.exponentialRampToValueAtTime(0.0001, ctx.currentTime + delay + 0.14);
        o.connect(g).connect(ctx.destination);
        o.start(ctx.currentTime + delay);
        o.stop(ctx.currentTime + delay + 0.15);
      });
    } catch {
      /* ignore */
    }
  };

  const clearAlert = () => {
    if (blinkRef.current !== null) {
      window.clearInterval(blinkRef.current);
      blinkRef.current = null;
    }
    document.title = baseTitle;
    try {
      notifRef.current?.close();
    } catch {
      /* ignore */
    }
    notifRef.current = null;
  };
  const stopBlink = clearAlert;
  const startBlink = () => {
    if (blinkRef.current !== null) return;
    let on = false;
    blinkRef.current = window.setInterval(() => {
      on = !on;
      document.title = on ? '● 新消息' : baseTitle;
    }, 900);
  };

  const alertNow = (badges: number, force = false) => {
    if (muted && !force) return;
    startBlink();
    beep();
    if (supported && Notification.permission === 'granted') {
      try {
        notifRef.current?.close();
        notifRef.current = new Notification(`${instName} 有新消息`, {
          body: badges > 0 ? `检测到 ${badges} 处未读，点开面板查看` : '点开面板查看',
          tag: `zhiwei-unread-${id}`,
        } as NotificationOptions);
      } catch {
        /* ignore */
      }
    }
  };

  // Query the backend toggle + subscribe to SSE.
  useEffect(() => {
    if (!id) return;
    let es: EventSource | null = null;
    let alive = true;
    api
      .unreadConfig(id)
      .then((cfg) => {
        if (!alive) return;
        setEnabled(!!cfg.enabled);
        setByEnv(!!cfg.byEnv);
        setPollSecState(cfg.pollSec);
        if (!cfg.enabled) return;
        setHasUnread(cfg.hasUnread && !dismissedRef.current);
        if (cfg.hasUnread && !dismissedRef.current) startBlink();
        es = new EventSource(`/api/apps/${id}/unread/events`);
        es.addEventListener('unread', (e) => {
          try {
            const d = JSON.parse((e as MessageEvent).data);
            if (!d.hasUnread) {
              // Red dot clicked away: revoke the red mark/flashing/system notification and allow the next new message to alert again.
              dismissedRef.current = false;
              setHasUnread(false);
              clearAlert();
              return;
            }
            setHasUnread(!dismissedRef.current);
            if (!dismissedRef.current) alertNow(d.badges || 0);
          } catch {
            /* ignore */
          }
        });
        es.onerror = () => {
          /* EventSource reconnects automatically */
        };
      })
      .catch(() => {
        /* backend toggle off or call failed: fail silently */
      });
    return () => {
      alive = false;
      es?.close();
      stopBlink();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, muted, instName, version]);

  // When the tab regains focus, stop flashing (the user has seen it).
  useEffect(() => {
    const onFocus = () => {
      if (document.visibilityState === 'visible') stopBlink();
    };
    document.addEventListener('visibilitychange', onFocus);
    window.addEventListener('focus', onFocus);
    return () => {
      document.removeEventListener('visibilitychange', onFocus);
      window.removeEventListener('focus', onFocus);
    };
  }, []);

  // [v0.7.3] Request desktop notification permission as soon as the app opens (same policy as the iframe clipboard permission; users no longer need to
  // click "enable desktop notification permission" in notification settings). Request once only when the backend has unread alerts enabled and permission is still default;
  // browsers silently ignore the request when a user gesture is required (permission stays default), and the manual button in notification settings remains the fallback.
  useEffect(() => {
    if (!supported || !enabled) return;
    if (typeof window === 'undefined' || !('Notification' in window)) return;
    if (Notification.permission !== 'default') return;
    const t = window.setTimeout(() => {
      void Notification.requestPermission()
        .then((p) => setPerm(p))
        .catch(() => {
          /* browser rejected the gesture-less request: keep default, manual button remains */
        });
    }, 1500); // wait for the first screen to settle before prompting, avoiding overlap with other overlays
    return () => window.clearTimeout(t);
  }, [supported, enabled]);

  const grant = async () => {
    if (!supported) return;
    try {
      const p = await Notification.requestPermission();
      setPerm(p);
    } catch {
      /* ignore */
    }
  };
  const toggleMute = () => {
    setMuted((v) => {
      const nv = !v;
      try {
        window.localStorage.setItem(muteKey(id), nv ? '1' : '0');
      } catch {
        /* ignore */
      }
      if (nv) stopBlink();
      return nv;
    });
  };
  const check = async () => {
    if (!id) return;
    try {
      const r = await api.unreadCheck(id);
      if (!r.hasUnread) {
        dismissedRef.current = false;
        setHasUnread(false);
        clearAlert();
        return;
      }
      setHasUnread(!dismissedRef.current);
      if (!dismissedRef.current) alertNow(r.badges || 0);
    } catch {
      /* ignore */
    }
  };
  const applyEnabled = async (on: boolean) => {
    try {
      const cfg = await api.unreadSetEnabled(on);
      setEnabled(!!cfg.enabled);
      setByEnv(!!cfg.byEnv);
      setPollSecState(cfg.pollSec);
      if (!cfg.enabled) stopBlink();
      // version increments -> the earlier effect tears down the old subscription and re-subscribes per the new toggle; no subscription while off.
      setVersion((v) => v + 1);
    } catch {
      /* ignore */
    }
  };
  const applyPollSec = async (sec: number) => {
    try {
      const cfg = await api.unreadSetEnabled(enabled, sec);
      setPollSecState(cfg.pollSec);
      setByEnv(!!cfg.byEnv);
    } catch {
      /* ignore */
    }
  };
  const refresh = () => setVersion((v) => v + 1);
  // Proactively unlock the alert sound: resume inside a user gesture (button click) so later SSE events can produce sound.
  const unlockAudio = () => {
    try {
      const Ctx = window.AudioContext || (window as any).webkitAudioContext;
      if (!Ctx) return;
      const ctx = audioCtxRef.current || (audioCtxRef.current = new Ctx());
      if (ctx.state === 'suspended') void ctx.resume();
    } catch {
      /* ignore */
    }
  };
  const testAlert = () => {
    unlockAudio();
    dismissedRef.current = false;
    alertNow(1, true); // the test ignores mute and forces a full alert demonstration
    setHasUnread(true);
  };
  const dismiss = () => {
    dismissedRef.current = true;
    setHasUnread(false);
    clearAlert();
  };

  return {
    enabled,
    byEnv,
    pollSec,
    muted,
    hasUnread,
    supported: supported && perm !== 'denied',
    grant,
    toggleMute,
    check,
    setEnabled: applyEnabled,
    setPollSec: applyPollSec,
    refresh,
    testAlert,
    dismiss,
  };
}
