// App list loading and polling: the sidebar / home / app view share one data source.
// Rapid page switching puts multiple requests in flight — use a sequence number so only
// the latest response is applied, preventing stale responses from overwriting new state.

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { api, type AppWithStatus } from './client';

const BUSY = ['downloading', 'extracting', 'installing'];

// ---- App data: shared by sidebar / home / app view, polled while installing ----
export interface InstancesState {
  instances: AppWithStatus[];
  loaded: boolean;
  reload: () => Promise<void>;
}
export const InstancesCtx = createContext<InstancesState>({ instances: [], loaded: false, reload: async () => {} });
export const useInstances = () => useContext(InstancesCtx);

export function useInstancesLoader(): InstancesState {
  const [instances, setInstances] = useState<AppWithStatus[]>([]);
  const [loaded, setLoaded] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  // Flipping through pages quickly stacks in-flight requests, and later ones may come back
  // first; the sequence number gates them so stale responses are dropped and never
  // overwrite the newer list
  const issued = useRef(0);
  const applied = useRef(0);
  const reload = useCallback(async () => {
    const seq = ++issued.current;
    try {
      const { apps } = await api.listApps();
      if (seq < applied.current) return;
      applied.current = seq;
      setInstances(apps);
    } catch {
      /* 401 is redirected to the login page by the api layer */
    } finally {
      setLoaded(true);
    }
  }, []);
  useEffect(() => {
    reload();
    return () => window.clearTimeout(timer.current);
  }, [reload]);
  useEffect(() => {
    window.clearTimeout(timer.current);
    if (instances.some((i) => BUSY.includes(i.appStatus.phase) || i.provision?.state === 'creating'))
      timer.current = window.setTimeout(reload, 1500);
    return () => window.clearTimeout(timer.current);
  }, [instances, reload]);
  // Stable context value: only changes identity when the data actually changes, so shell consumers
  // don't re-render on unrelated parent state (sidebar collapse, nav position, resize, password modal).
  return useMemo(() => ({ instances, loaded, reload }), [instances, loaded, reload]);
}
