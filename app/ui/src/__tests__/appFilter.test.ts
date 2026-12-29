// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from 'vitest';
import type { AppWithStatus } from '../client';
import { APP_FILTER_KEY, filterAppInstances, loadAppFilter, saveAppFilter } from '../shell/appFilter';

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

describe('app list display filter', () => {
  beforeEach(() => {
    localStorage.removeItem(APP_FILTER_KEY);
  });

  it('all keeps everything', () => {
    expect(filterAppInstances(list, 'all')).toEqual(list);
  });

  it('running keeps only st-on (online, installed apps)', () => {
    expect(filterAppInstances(list, 'running').map((i) => i.id)).toEqual(['on']);
  });

  it('hideStopped hides st-off (stopped / not created) but keeps busy/warn/fail', () => {
    expect(filterAppInstances(list, 'hideStopped').map((i) => i.id)).toEqual(['on', 'busy']);
  });

  it('persists mode to localStorage and falls back to all', () => {
    expect(loadAppFilter()).toBe('all');
    saveAppFilter('running');
    expect(localStorage.getItem(APP_FILTER_KEY)).toBe('running');
    expect(loadAppFilter()).toBe('running');
    saveAppFilter('hideStopped');
    expect(loadAppFilter()).toBe('hideStopped');
    localStorage.setItem(APP_FILTER_KEY, 'bogus');
    expect(loadAppFilter()).toBe('all');
  });
});
