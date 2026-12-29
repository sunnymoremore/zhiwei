// 应用列表（侧栏「应用」菜单 / 主页「我的应用」网格）展示筛选：
// all=全部；running=仅已启动（在线）；hideStopped=隐藏已停用（已停止 / 未创建）。
// 状态存 localStorage，两处共享并通过自定义事件同页同步；不影响系统管理页的应用列表。
import { useEffect, useState } from 'react';
import type { AppWithStatus } from '../client';
import { appStatusOf } from './appStatus';

export type AppFilterMode = 'all' | 'running' | 'hideStopped';
export const APP_FILTER_KEY = 'zhiwei_app_filter';
const CHANGE_EVENT = 'zhiwei:app-filter';

export function loadAppFilter(): AppFilterMode {
  try {
    const v = localStorage.getItem(APP_FILTER_KEY);
    if (v === 'running' || v === 'hideStopped') return v;
  } catch {
    // 隐私模式 / 禁用 localStorage
  }
  return 'all';
}

export function saveAppFilter(mode: AppFilterMode): void {
  try {
    localStorage.setItem(APP_FILTER_KEY, mode);
  } catch {
    // 忽略存储失败
  }
  window.dispatchEvent(new CustomEvent(CHANGE_EVENT, { detail: mode }));
}

export function useAppFilter(): [AppFilterMode, (mode: AppFilterMode) => void] {
  const [mode, setMode] = useState<AppFilterMode>(loadAppFilter);
  useEffect(() => {
    const onCustom = (e: Event) => {
      const v = (e as CustomEvent<AppFilterMode>).detail;
      if (v === 'all' || v === 'running' || v === 'hideStopped') setMode(v);
    };
    const onStorage = (e: StorageEvent) => {
      if (e.key === APP_FILTER_KEY) setMode(loadAppFilter());
    };
    window.addEventListener(CHANGE_EVENT, onCustom);
    window.addEventListener('storage', onStorage);
    return () => {
      window.removeEventListener(CHANGE_EVENT, onCustom);
      window.removeEventListener('storage', onStorage);
    };
  }, []);
  return [mode, saveAppFilter];
}

// 纯函数：按模式过滤应用列表。running 仅留 st-on；hideStopped 排除 st-off（已停止/未创建）。
export function filterAppInstances(instances: AppWithStatus[], mode: AppFilterMode): AppWithStatus[] {
  if (mode === 'all') return instances;
  if (mode === 'running') return instances.filter((i) => appStatusOf(i).cls === 'st-on');
  return instances.filter((i) => appStatusOf(i).cls !== 'st-off');
}
