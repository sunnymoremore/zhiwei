// Session container. Provides "who is visiting" as the single source of truth for the whole panel.
// Design notes:
//   1. One identity probe on startup; failure is treated as signed out;
//   2. Race protection via an epoch counter: every mutation bumps it, and a probe
//      only commits when its epoch is still the newest — a stale response can never
//      overwrite a freshly signed-in user;
//   3. Callbacks keep stable references via useCallback, so downstream re-renders stay minimal.
import { createContext, useCallback, useContext, useEffect, useMemo, useReducer, useRef, type ReactNode } from 'react';
import { api, type PanelAccount } from './client';

export interface SessionContextValue {
  user: PanelAccount | null;
  loading: boolean;
  refresh: () => Promise<void>;
  login: (username: string, password: string) => Promise<void>;
  logout: () => Promise<void>;
}

interface SessionSnapshot {
  user: PanelAccount | null;
  loading: boolean;
}

type SessionAction = { op: 'resolved'; user: PanelAccount | null } | { op: 'settled' };

function reduceSession(state: SessionSnapshot, action: SessionAction): SessionSnapshot {
  switch (action.op) {
    case 'resolved':
      return { user: action.user, loading: false };
    case 'settled':
      return { ...state, loading: false };
  }
}

const SessionContext = createContext<SessionContextValue | null>(null);

export function AuthProvider({ children }: { children: ReactNode }) {
  const [snapshot, dispatch] = useReducer(reduceSession, { user: null, loading: true });
  const epoch = useRef(0);
  // Guards a dispatch so it only lands when no newer login/logout superseded it.
  const freshest = useCallback((ticket: number) => ticket === epoch.current, []);

  const refresh = useCallback(async () => {
    const ticket = ++epoch.current;
    try {
      const profile = await api.me();
      if (freshest(ticket)) dispatch({ op: 'resolved', user: profile.user });
    } catch (e) {
      if (!freshest(ticket)) return;
      // 区分「确认未登录」与「传输失败」：一次网络抖动/离线会抛 fetch 的 TypeError，此时不应把
      // 仍有效的会话误清成登出（否则刷新页面就掉登录）。只结束 loading、保留当前 user；
      // 真正的鉴权失败（401/带消息的 Error）才清空。
      if (e instanceof TypeError) dispatch({ op: 'settled' });
      else dispatch({ op: 'resolved', user: null });
    }
  }, [freshest]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const login = useCallback(async (username: string, password: string) => {
    const result = await api.login(username, password);
    epoch.current++; // invalidate older probes: otherwise a slow response could overwrite a just-signed-in user with null
    dispatch({ op: 'resolved', user: result.user });
  }, []);

  const logout = useCallback(async () => {
    epoch.current++;
    await api.logout().catch(() => undefined); // clear the local session even when the network call fails
    dispatch({ op: 'resolved', user: null });
  }, []);

  const value = useMemo(
    () => ({ user: snapshot.user, loading: snapshot.loading, refresh, login, logout }),
    [snapshot, refresh, login, logout],
  );
  return <SessionContext.Provider value={value}>{children}</SessionContext.Provider>;
}

export function useAuth(): SessionContextValue {
  const ctx = useContext(SessionContext);
  if (!ctx) throw new Error('useAuth 必须在 AuthProvider 内使用');
  return ctx;
}
