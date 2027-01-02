// 主页状态统计筛选（1.4.0 休眠独立分区）：统计格点击筛选的纯函数。
// 侧栏应用列表分「在线 / 休眠中」两组；主页「应用 / 在线 / 休眠」统计格驱动 filterAppInstances。
import { describe, expect, it } from 'vitest';
import type { AppWithStatus } from '../client';
import { filterAppInstances } from '../shell/appFilter';

function inst(overrides: Partial<AppWithStatus>): AppWithStatus {
  return {
    id: 'x',
    name: 'app',
    kind: 'wechat',
    icon: '',
    guest: 'running',
    appStatus: { installed: true, phase: 'ready', version: '1.0', message: '', percent: -1 },
    provision: null,
    ...overrides,
  } as AppWithStatus;
}

const online = inst({ id: 'on', guest: 'running', appStatus: { installed: true, phase: 'ready' } as any });
const stopped = inst({ id: 'off', guest: 'stopped', appStatus: { installed: true, phase: 'ready' } as any });
const missing = inst({ id: 'missing', guest: 'missing', appStatus: { installed: false, phase: 'ready' } as any });
const busy = inst({ id: 'busy', guest: 'running', appStatus: { installed: false, phase: 'downloading' } as any });
const sleeping = inst({ id: 'sleep', guest: 'stopped', sleeping: true, appStatus: { installed: true, phase: 'ready' } as any });
const list = [online, stopped, missing, busy, sleeping];

describe('home stat filter', () => {
  it('all keeps everything', () => {
    expect(filterAppInstances(list, 'all')).toEqual(list);
  });

  it('on keeps only online (st-on) apps', () => {
    expect(filterAppInstances(list, 'on').map((i) => i.id)).toEqual(['on']);
  });

  it('sleep keeps only sleeping apps', () => {
    expect(filterAppInstances(list, 'sleep').map((i) => i.id)).toEqual(['sleep']);
  });
});
