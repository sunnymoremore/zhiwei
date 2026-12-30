// 主页状态统计筛选（v1.3.0 反馈）：统计格点击筛选的纯函数。
// 侧栏应用列表固定只显示在线应用（不再有下拉）；主页「应用 / 在线 / 离线-其它」统计格驱动 filterAppInstances。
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
const list = [online, stopped, missing, busy];

describe('home stat filter', () => {
  it('all keeps everything', () => {
    expect(filterAppInstances(list, 'all')).toEqual(list);
  });

  it('on keeps only online (st-on) apps', () => {
    expect(filterAppInstances(list, 'on').map((i) => i.id)).toEqual(['on']);
  });

  it('off keeps everything that is not online (stopped / missing / busy / warn / failed)', () => {
    expect(filterAppInstances(list, 'off').map((i) => i.id)).toEqual(['off', 'missing', 'busy']);
  });
});
