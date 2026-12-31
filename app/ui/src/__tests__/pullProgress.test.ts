// 应用镜像拉取进度文案（v1.3.0）：只显示当前层字节与层序，避免多层并发累加导致的假回跳。
import { describe, expect, it } from 'vitest';
import { createProgressText } from '../client';

describe('createProgressText（当前层进度）', () => {
  it('显示当前层字节与层序号', () => {
    expect(
      createProgressText({
        state: 'creating',
        step: 'pulling',
        downloadedMB: 706,
        totalMB: 1024,
        layerIndex: 2,
        layerTotal: 12,
      }),
    ).toBe('下载安装中 · 当前层 706 MB/1.0 GB · 第 2/12 层');
  });

  it('总量用 GB 表示，字节小于 1024MB 显示 MB', () => {
    expect(
      createProgressText({
        state: 'creating',
        step: 'pulling',
        downloadedMB: 5,
        totalMB: 100,
        layerIndex: 1,
        layerTotal: 8,
      }),
    ).toBe('下载安装中 · 当前层 5 MB/100 MB · 第 1/8 层');
  });

  it('无层信息时只显示当前层字节', () => {
    expect(
      createProgressText({ state: 'creating', step: 'pulling', downloadedMB: 300, totalMB: 512 }),
    ).toBe('下载安装中 · 当前层 300 MB/512 MB');
  });

  it('尚未下载时给出连接提示与层序', () => {
    expect(
      createProgressText({ state: 'creating', step: 'pulling', layerIndex: 1, layerTotal: 12 }),
    ).toBe('下载安装中 · 正在连接镜像源拉取应用镜像 · 第 1/12 层（首次约 1~2GB）…');
  });

  it('非 pulling 阶段提示容器创建中', () => {
    expect(createProgressText({ state: 'creating', step: 'container' })).toBe(
      '下载安装中 · 镜像已就绪，正在创建容器…',
    );
  });
});
