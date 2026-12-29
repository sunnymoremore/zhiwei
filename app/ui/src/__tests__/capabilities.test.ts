import { describe, it, expect } from 'vitest';
import { APP_FEATURES, APP_PRESETS, appHasFeature, appPreset, type AppKind } from '../client.js';

const TYPES: AppKind[] = ['wechat', 'chromium', 'qq', 'custom', 'github', 'thunderbird', 'betterbird', 'workbuddy'];

describe('前端应用能力矩阵', () => {
  it('覆盖全部应用类型', () => {
    for (const t of TYPES) {
      expect(APP_FEATURES[t], `features/${t}`).toBeDefined();
      expect(APP_PRESETS[t], `profiles/${t}`).toBeDefined();
    }
    expect(new Set(Object.keys(APP_FEATURES))).toEqual(new Set(TYPES));
    expect(new Set(Object.keys(APP_PRESETS))).toEqual(new Set(TYPES));
  });

  it('能力判定与后端一致（核心约束）', () => {
    expect(appHasFeature('wechat', 'ai')).toBe(true);
    expect(appHasFeature('qq', 'ai')).toBe(false);
    expect(appHasFeature('qq', 'sched')).toBe(false);
    expect(appHasFeature('chromium', 'ai')).toBe(false);
    expect(appHasFeature('chromium', 'link')).toBe(true);
    expect(appHasFeature('github', 'display')).toBe(true);
    expect(appHasFeature('github', 'link')).toBe(true);
    expect(appHasFeature('github', 'ai')).toBe(false);
    expect(appHasFeature(undefined, 'ai')).toBe(true);
  });

  it('needsInstall 与能力一致：浏览器应用无需下载', () => {
    expect(appPreset('chromium').needsInstall).toBe(false);
    expect(appPreset('github').needsInstall).toBe(false);
    expect(appPreset('wechat').needsInstall).toBe(true);
    expect(appPreset('qq').needsInstall).toBe(true);
    expect(appPreset('thunderbird').needsInstall).toBe(true);
    expect(appPreset('betterbird').needsInstall).toBe(true);
    expect(appPreset('workbuddy').needsInstall).toBe(true);
    expect(appPreset(undefined).label).toBe('微信');
  });

  it('能力表无多余项（每项都是已知能力）', () => {
    const KNOWN = new Set(['display', 'notify', 'ai', 'sched', 'link']);
    for (const t of TYPES) {
      for (const f of APP_FEATURES[t]) expect(KNOWN.has(f), `${t}/${f}`).toBe(true);
    }
  });
});
