// 自适应轮询域（0.2.2）：全局策略开关 / 档位 / 各应用实时状态。管理员配置项。
import { useCallback, useEffect, useState } from 'react';
import { api } from '../../client';

export interface AdaptiveState {
  enabled: boolean;
  profile: string;
  states: Record<string, { currentSec: number; band: string; bandMult: number; reason: string; missStreak: number }>;
}

export function useAdaptivePoll(opts: {
  isAdmin: boolean;
  toast: (msg: string, kind?: 'ok' | 'error' | 'info') => void;
  showSettings: boolean;
  settingsTab: string;
}) {
  const { isAdmin, toast, showSettings, settingsTab } = opts;
  const [adaptive, setAdaptive] = useState<AdaptiveState | null>(null);
  const [adaptiveBusy, setAdaptiveBusy] = useState(false);

  // 进入通知页签时拉取配置 + 各应用实时状态
  const load = useCallback(async () => {
    if (!isAdmin) return;
    try {
      setAdaptive(await api.adaptivePollConfig());
    } catch {
      /* 静默 */
    }
  }, [isAdmin]);

  useEffect(() => {
    if (showSettings && settingsTab === 'notify') void load();
  }, [showSettings, settingsTab, load]);

  const saveAdaptive = async (patch: { enabled?: boolean; profile?: string }) => {
    setAdaptiveBusy(true);
    try {
      const cfg = await api.adaptivePollSave(patch);
      setAdaptive((prev) => ({ ...cfg, states: prev?.states || {} }));
      toast('轮询策略已保存', 'ok');
    } catch (e: any) {
      toast(e?.message || '保存失败', 'error');
    } finally {
      setAdaptiveBusy(false);
    }
  };

  return { adaptive, adaptiveBusy, saveAdaptive };
}
