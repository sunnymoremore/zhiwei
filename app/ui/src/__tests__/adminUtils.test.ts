import { describe, expect, it } from 'vitest';
import { appRebuildNotice, mountRowState } from '../pages/adminUtils';

describe('mountDrift 角标映射（12-16 验收）', () => {
  it('漂移应用挂「配置待生效」角标', () => {
    expect(appRebuildNotice({ mountDrift: true })).toEqual({ badge: '配置待生效', sub: '挂载配置有更新，重建后生效' });
  });
  it('无漂移无 pending → 静默无角标', () => {
    expect(appRebuildNotice({})).toBeNull();
    expect(appRebuildNotice({ mountDrift: false, rebuildHint: null })).toBeNull();
  });
  it('snake_case mount_drift 同样触发角标（12-16 验收口径）', () => {
    expect(appRebuildNotice({ mount_drift: true })?.badge).toBe('配置待生效');
    expect(appRebuildNotice({ mount_drift: false, mountDrift: false })).toBeNull();
  });
  it('pending 原因优先展示', () => {
    expect(appRebuildNotice({ rebuildHint: { pending: '共享设置变更（dir=/srv/s ro=false）' } })?.sub).toContain('共享设置变更');
  });
});

describe('共享库挂载行状态（FilesTab 挂载管理）', () => {
  it('已挂载=绿色✓，待挂载=黄色⚠，进行中=挂载中', () => {
    expect(mountRowState({ sharedMounted: true })).toEqual({ text: '已挂载 ✓', tone: 'ok' });
    expect(mountRowState({ sharedMounted: false })).toEqual({ text: '待挂载 ⚠', tone: 'warn' });
    expect(mountRowState({ sharedMounted: false }, true).text).toBe('挂载中…');
  });
});
